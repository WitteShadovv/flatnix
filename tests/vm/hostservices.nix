# SPDX-License-Identifier: GPL-3.0-or-later
#
# vm-host-services: forwarding paths that need a host service or a device
# (docs/roadmap-v2.md 6.14), each with a granted app and one without the
# grant (`plain`: ipc and wayland only):
#   * cups: a CUPS daemon with a queue on a printer that is not there (the
#     queue is disabled, so jobs wait in the spool). An app with
#     sockets=cups gets the host's /run/cups/cups.sock at
#     /var/run/cups/cups.sock, `lpstat -H` names that socket, and `lp`
#     queues a job that the host sees owned by alice with the app's data in
#     the spool. With CUPS_SERVER naming another socket path on the host
#     (a bind mount of the same socket), that socket is the one bound. A
#     symbolic link, a host:port and a ~/.cups/client.conf that names a
#     socket outside /run/cups are not followed: the default socket is
#     bound. plain has no CUPS socket, and `lp` fails;
#   * pcsc: pcscd with vsmartcard's virtual reader. An app with
#     sockets=pcsc gets the socket at /run/pcscd/pcscd.comm
#     (PCSCLITE_CSOCK_NAME) and lists the reader; plain has no socket and
#     lists nothing, even when it names the host path itself;
#   * per-app-dev-shm: two instances of one app with
#     --allow=per-app-dev-shm share /dev/shm (each sees what the other
#     writes, both ways), which is $XDG_RUNTIME_DIR/.flatpak/<app>/dev-shm ->
#     /dev/shm/flatpak-<app>-XXXXXX on the host, with Flatpak's
#     .flatpak-tmpdir marker. A second app with the same grant, plain and
#     the host's /dev/shm do not see the file. While an instance runs, a
#     launch of another app past the 3 s grace leaves the directory and
#     the link alone. After the last instance exits, the next launch (of
#     any app, as in Flatpak's garbage collection) removes the directory
#     and the link;
#   * USB portal: a QEMU usb-serial device (vendor 0403, product 6001) next
#     to QEMU's usb-tablet (0627:0001) and the root hub. The portal's
#     EnumerateDevices answers from the [USB Devices] group of the caller's
#     /.flatpak-info: --usb=vnd:0403 lists exactly the serial device,
#     --usb=vnd:0627+dev:0001 exactly the tablet, --usb=all with
#     --nousb=vnd:0403 everything but the serial device, and an app without
#     a list nothing. --device=usb gives raw access to /dev/bus/usb (plain
#     has none) and does not change what the portal lists.
#     AcquireDevices goes through xdg-desktop-portal to a stand-in backend
#     (usbbackend.py) for the consent step, which answers from a file the
#     test writes: refused, the app gets a cancelled Response and no fd;
#     approved, FinishAcquireDevices hands over a read-only fd on the
#     device's usbfs node whose descriptor names the device, and the
#     permission store records the approval under that app's id. Each app
#     is asked and recorded under its own id: a second app with the same
#     list (another app id) is asked for its own id, and a refusal leaves
#     no entry for it in the store. Writable access
#     to a node the user cannot write, a device outside the app's list
#     (hidden, another vendor, no list at all, --device=usb only) and an
#     unknown id are refused before the consent step is asked.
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
    pkgs.gnugrep
    (lib.getBin pkgs.cups)
    pkgs.pcsc-tools
    (lib.getBin pkgs.glib)
    pkgs.python3
    usbClient
  ];
  py = pkgs.python3.withPackages (ps: [ ps.pygobject3 ]);
  typelibs = lib.concatStringsSep ":" [
    "${lib.getLib pkgs.glib}/lib/girepository-1.0"
    "${lib.getLib pkgs.gobject-introspection}/lib/girepository-1.0"
  ];
  # the app's side of the USB portal (usbclient.py)
  usbClient = pkgs.writeShellScriptBin "vmtest-usbclient" ''
    export GI_TYPELIB_PATH=${typelibs}
    exec ${py}/bin/python3 -I ${./usbclient.py} "$@"
  '';
  # A GUI app whose bin/ entry runs its arguments.
  mkApp =
    pname:
    pkgs.runCommand "${pname}-1" { } ''
      mkdir -p $out/bin $out/share/applications
      cat > $out/bin/${pname} <<EOF
      #!${pkgs.bash}/bin/bash
      export PATH=${toolPath}
      exec "\$@"
      EOF
      chmod 0755 $out/bin/${pname}
      cat > $out/share/applications/${pname}.desktop <<EOF
      [Desktop Entry]
      Type=Application
      Name=flatnix VM test (${pname})
      Exec=${pname}
      Terminal=false
      Categories=Utility;
      EOF
    '';
  base = [
    "--share=ipc"
    "--socket=wayland"
  ];
  perms = {
    plain = [ ];
    cups = [ "--socket=cups" ];
    pcsc = [ "--socket=pcsc" ];
    shm = [ "--allow=per-app-dev-shm" ];
    shm2 = [ "--allow=per-app-dev-shm" ];
    usbvnd = [ "--usb=vnd:0403" ];
    usbvnd2 = [ "--usb=vnd:0403" ];
    usbdev = [ "--usb=vnd:0627+dev:0001" ];
    usbhide = [
      "--usb=all"
      "--nousb=vnd:0403"
    ];
    devusb = [ "--device=usb" ];
  };
  apps = lib.mapAttrs (n: _: mkApp "flatnix-vmtest-hs-${n}") perms;
  # xdg-desktop-portal exports org.freedesktop.portal.Usb only when a
  # backend implements org.freedesktop.impl.portal.Usb (GNOME's and KDE's
  # do, the gtk one of the test session does not). Enumeration happens in
  # the frontend, from the caller's /.flatpak-info; the backend is asked
  # only when an app acquires a device: the consent step. The stand-in
  # (usbbackend.py) answers it from usbConsent ("allow" or anything else)
  # and records each call in usbLog.
  usbBackendName = "org.freedesktop.impl.portal.desktop.vmtestusb";
  usbConsent = "/tmp/vmtest-usb-consent";
  usbLog = "/tmp/vmtest-usb-backend.log";
  usbBackendExec = pkgs.writeShellScript "vmtest-usb-portal-backend" ''
    export GI_TYPELIB_PATH=${typelibs}
    exec ${py}/bin/python3 -I ${./usbbackend.py} ${usbConsent} ${usbLog}
  '';
  usbBackend = pkgs.runCommand "vmtest-usb-portal-backend" { } ''
    mkdir -p $out/share/xdg-desktop-portal/portals $out/share/dbus-1/services
    cat > $out/share/xdg-desktop-portal/portals/vmtestusb.portal <<EOF
    [portal]
    DBusName=${usbBackendName}
    Interfaces=org.freedesktop.impl.portal.Usb;
    EOF
    cat > $out/share/dbus-1/services/${usbBackendName}.service <<EOF
    [D-BUS Service]
    Name=${usbBackendName}
    Exec=${usbBackendExec}
    EOF
  '';
in
{
  name = "flatnix-host-services";

  nodes.machine =
    { config, ... }:
    {
      imports = [
        flatnixModule
        common.sessionModule
      ];
      security.flatnix = {
        enable = true;
        apps = lib.mapAttrs' (
          n: p:
          lib.nameValuePair "flatnix-vmtest-hs-${n}" {
            replacePermissions = true;
            permissions = base ++ p;
          }
        ) perms;
      };
      environment.systemPackages = lib.attrValues apps;
      xdg.portal = {
        extraPortals = [ usbBackend ];
        config.common."org.freedesktop.impl.portal.Usb" = "vmtestusb";
      };

      services = {
        # CUPS on its local socket; the queue's device does not exist, and
        # the test disables the queue, so a job stays in the spool.
        printing.enable = true;
        # pcscd with a virtual reader. The plain pcsc-lite build: the one
        # with polkit asks polkit about each client, and the test's runuser
        # sessions are no logind sessions; what polkit allows is not
        # flatnix's concern here.
        pcscd = {
          enable = true;
          package = pkgs.pcsclite;
          # NixOS puts the readers' configuration into /etc/reader.conf.d as a
          # link (since 2026-12), and pcscd skips links there
          extraArgs = [
            "--config"
            "${pkgs.writeText "reader.conf" (lib.concatLines config.services.pcscd.readerConfigs)}"
          ];
        };
        vsmartcard-vpcd.enable = true;
      };
      hardware.printers.ensurePrinters = [
        {
          name = "vmtest";
          deviceUri = "usb://flatnix/vmtest";
          model = "drv:///sample.drv/deskjet.ppd";
        }
      ];

      # a USB device with a vendor of its own, next to the tablet that the
      # test VM always has. On an xHCI controller of its own: the default
      # bus of the q35 machine is EHCI, which does not take a full-speed
      # device such as usb-serial. The serial device attaches only once its
      # chardev backend is open, which a null chardev never is; a file one
      # is at once.
      virtualisation.qemu.options = [
        "-device qemu-xhci,id=vmtestxhci"
        "-chardev file,id=vmtestserial,path=/dev/null"
        "-device usb-serial,bus=vmtestxhci.0,chardev=vmtestserial"
      ];
    };

  testScript =
    { nodes, ... }:
    common.prelude ({ inherit preconditionsOnly; } // common.nodeCfg nodes)
    + ''
      SW = "/run/current-system/sw/bin"
      # the host's own look at the reader: the store path, since pcsc-tools
      # in the system profile would be wrapped (it ships desktop entries)
      PCSC_SCAN = "${pkgs.pcsc-tools}/bin/pcsc_scan"


      def app(n: str) -> str:
          return f"{SW}/flatnix-vmtest-hs-{n}"


      def inside(n: str, cmd: str, env: str = "") -> tuple[int, str, str]:
          """(status, stdout, launcher stderr) of the shell command `cmd` in app n's sandbox."""
          err = f"/tmp/hs-{n}.err"
          status, out = machine.execute(as_alice(f"{env} {app(n)} bash -c {shlex.quote(cmd)} 2>{err}"))  # noqa: F821
          return status, out, machine.execute(f"cat {err}")[1]  # noqa: F821


      def inside_ok(n: str, cmd: str, env: str = "") -> str:
          status, out, err = inside(n, cmd, env)
          check(status == 0, f"{n}: `{cmd}` exited {status}:\n{out}\n{err[-3000:]}")
          return out


      def bind_source(n: str, dest: str, env: str = "") -> str | None:
          """Real path of the host socket bound at dest in app n's dry run
          (`--ro-bind-fd {fd:socket:SRC} dest`), or None. The launcher
          writes where dest is in the sandbox, whose /var/run is a link."""
          dest = dest.replace("/var/run/", "/run/")
          run, prof, _ = wrapper_script(app(n))
          argv = json.loads(alice(f"{env} {run} --profile {prof} --print-bwrap-args=json -- true"))["bwrap"]
          for i in range(len(argv) - 2):
              if argv[i] == "--ro-bind-fd" and argv[i + 2] == dest:
                  m = re.fullmatch(r"\{fd:socket:(.*)\}", argv[i + 1])
                  return m.group(1) if m else argv[i + 1]
          return None


      ids = {n: read_json(wrapper_script(app(n))[1])["appId"] for n in ("plain", "cups", "pcsc", "shm", "shm2", "usbvnd", "usbvnd2", "usbdev", "usbhide", "devusb")}

      with subtest("session preconditions (sway, portal, host services)"):
          start_session(control=False)

      if not CFG["preconditionsOnly"]:
          with subtest("cups: the granted app prints through the host's socket"):
              machine.wait_until_succeeds("lpstat -p vmtest", timeout=120)
              # jobs wait in the spool instead of going to the missing device
              sh("cupsdisable vmtest")
              check("/var/run/cups/cups.sock" in sh("lpstat -H"), "host: CUPS is not on its socket")
              out = inside_ok("cups", "test -S /var/run/cups/cups.sock && lpstat -H")
              check(out.strip() == "/var/run/cups/cups.sock", f"cups: lpstat -H: {out!r}")
              out = inside_ok("cups", "echo FLATNIX-VMTEST-PRINT-1 | lp -d vmtest -t flatnix-vmtest-1")
              m = re.search(r"request id is (vmtest-[0-9]+)", out)
              check(m is not None, f"cups: lp: {out!r}")
              assert m is not None
              job = m.group(1)
              q = sh("lpstat -W not-completed -o vmtest")
              check(re.search(rf"^{job}\s+alice\s", q, re.M) is not None, f"host queue lacks {job} by alice:\n{q}")
              machine.wait_until_succeeds("grep -l FLATNIX-VMTEST-PRINT-1 /var/spool/cups/d*", timeout=30)

          with subtest("cups: CUPS_SERVER names the socket that is bound"):
              # the same socket at a second path (a bind mount, not a
              # symlink: a symlink in CUPS_SERVER is refused, below)
              sh("touch /run/vmtest-cups.sock && mount --bind /run/cups/cups.sock /run/vmtest-cups.sock")
              # the bind is of the checked socket itself (its real path)
              src = bind_source("cups", "/var/run/cups/cups.sock")
              check(src == "/run/cups/cups.sock", f"cups: default bind source {src}")
              src = bind_source("cups", "/var/run/cups/cups.sock", "CUPS_SERVER=/run/vmtest-cups.sock")
              check(src == "/run/vmtest-cups.sock", f"cups (CUPS_SERVER): bind source {src}")
              # a symlink named by CUPS_SERVER is not followed: the default
              # socket is bound instead
              sh("ln -sfn /run/cups/cups.sock /run/vmtest-cups-link.sock")
              src = bind_source("cups", "/var/run/cups/cups.sock", "CUPS_SERVER=/run/vmtest-cups-link.sock")
              check(src == "/run/cups/cups.sock", f"cups (CUPS_SERVER symlink): bind source {src}")
              # a client.conf (an app may write ~/.cups) cannot name a
              # socket outside /run/cups: the default is bound instead
              alice(f"mkdir -p {HOME}/.cups && echo 'ServerName {RUNTIME}/bus' > {HOME}/.cups/client.conf")
              src = bind_source("cups", "/var/run/cups/cups.sock")
              check(src == "/run/cups/cups.sock", f"cups (client.conf naming the session bus): bind source {src}")
              alice(f"rm -r {HOME}/.cups")
              check(bind_source("plain", "/var/run/cups/cups.sock") is None, "plain: CUPS socket bound")
              out = inside_ok("cups", "lpstat -H; echo FLATNIX-VMTEST-PRINT-2 | lp -d vmtest", "CUPS_SERVER=/run/vmtest-cups.sock")
              check(out.splitlines()[0] == "/var/run/cups/cups.sock", f"cups (CUPS_SERVER): {out!r}")
              machine.wait_until_succeeds("grep -l FLATNIX-VMTEST-PRINT-2 /var/spool/cups/d*", timeout=30)
              # a name that is no socket path (host:port) falls back to the default
              out = inside_ok("cups", "lpstat -H", "CUPS_SERVER=localhost:631")
              check(out.strip() == "/var/run/cups/cups.sock", f"cups (CUPS_SERVER=host:port): {out!r}")

          with subtest("cups: no grant, no printing"):
              status, out, err = inside("plain", "test ! -e /var/run/cups/cups.sock && test ! -e /run/cups/cups.sock && echo NOSOCK")
              check(status == 0 and "NOSOCK" in out, f"plain sees a CUPS socket: {out}\n{err[-2000:]}")
              status, out, err = inside("plain", "echo FLATNIX-VMTEST-PRINT-3 | lp -d vmtest")
              check(status != 0, f"plain: lp worked: {out}")
              check(machine.execute("grep -l FLATNIX-VMTEST-PRINT-3 /var/spool/cups/d*")[0] != 0, "plain's job reached the spool")

          with subtest("pcsc: the granted app lists the virtual reader"):
              machine.wait_for_unit("pcscd.socket")
              host = sh(f"timeout 30 {PCSC_SCAN} -r 2>&1")
              check("Virtual PCD" in host, f"host: no virtual reader:\n{host}")
              out = inside_ok("pcsc", 'echo "SOCK=$PCSCLITE_CSOCK_NAME"; test -S /run/pcscd/pcscd.comm && timeout 30 pcsc_scan -r 2>&1')
              check("SOCK=/run/pcscd/pcscd.comm" in out, f"pcsc: PCSCLITE_CSOCK_NAME: {out}")
              check("Virtual PCD" in out, f"pcsc: reader missing:\n{out}")
              check(bind_source("pcsc", "/run/pcscd/pcscd.comm") == "/run/pcscd/pcscd.comm", "pcsc: bind source")
              check(bind_source("plain", "/run/pcscd/pcscd.comm") is None, "plain: pcscd socket bound")

          with subtest("pcsc: no grant, no reader"):
              status, out, err = inside("plain", "test ! -e /run/pcscd/pcscd.comm && echo NOSOCK; PCSCLITE_CSOCK_NAME=/run/pcscd/pcscd.comm timeout 30 pcsc_scan -r 2>&1")
              check("NOSOCK" in out, f"plain sees the pcscd socket: {out}\n{err[-2000:]}")
              check("Virtual PCD" not in out, f"plain lists the reader:\n{out}")

          with subtest("per-app-dev-shm: instances of one app share /dev/shm"):
              A = ids["shm"]
              # instance 1 writes, waits until instance 2 answers, and then
              # stays running (holding the per-app lock) until the test lets
              # it go, so the checks below run while the directory is in use
              alice(
                  f"{app('shm')} bash -c 'echo FROM-1 > /dev/shm/vmtest-shm; "
                  "for i in $(seq 600); do test -e /dev/shm/vmtest-release && break; sleep 0.1; done; "
                  "cat /dev/shm/vmtest-release; "
                  "for i in $(seq 3000); do test -e /dev/shm/vmtest-done && break; sleep 0.1; done; "
                  "echo EXIT-1' >/tmp/hs-shm1.log 2>&1 &"
              )
              machine.wait_until_succeeds(f"ls /dev/shm/flatpak-{A}-*/vmtest-shm", timeout=60)
              out = inside_ok("shm", "cat /dev/shm/vmtest-shm; echo FROM-2 > /dev/shm/vmtest-release")
              check(out.strip() == "FROM-1", f"shm instance 2: {out!r}")
              machine.wait_until_succeeds("grep -qx FROM-2 /tmp/hs-shm1.log", timeout=60)
              # where it lives on the host
              link = f"{RUNTIME}/.flatpak/{A}/dev-shm"
              target = sh(f"readlink {link}").strip()
              check(re.fullmatch(rf"/dev/shm/flatpak-{re.escape(A)}-[A-Za-z0-9]{{6}}", target) is not None, f"dev-shm link: {target!r}")
              st = sh(f"stat -c '%U %a' {target}").split()
              check(st == ["alice", "700"], f"{target}: owner/mode {st}")
              sh(f"test -f {target}/.flatpak-tmpdir")
              sh("test ! -e /dev/shm/vmtest-shm")

          with subtest("per-app-dev-shm: another app, plain and the host do not see it"):
              for n in ("shm2", "plain"):
                  out = inside_ok(n, "test -e /dev/shm/vmtest-shm && echo SEEN || echo UNSEEN")
                  check(out.strip() == "UNSEEN", f"{n} sees the shm file of {A}")
              # the second app got a directory of its own
              t2 = sh(f"readlink {RUNTIME}/.flatpak/{ids['shm2']}/dev-shm").strip()
              check(t2 != target and t2.startswith(f"/dev/shm/flatpak-{ids['shm2']}-"), f"shm2 dev-shm: {t2!r}")
              check(machine.execute("grep -qx EXIT-1 /tmp/hs-shm1.log")[0] != 0, "shm instance 1 exited early")  # noqa: F821

          with subtest("per-app-dev-shm: kept while an instance runs"):
              # past the 3 s grace on the per-app lock file, a launch of
              # another app must leave a running instance's directory alone
              sh(f"sleep 4; test $(( $(date +%s) - $(stat -c %Y {RUNTIME}/.flatpak/{A}/.ref) )) -gt 3")
              alice(f"{app('plain')} true")
              sh(f"test -f {target}/vmtest-shm && test -f {target}/.flatpak-tmpdir")
              check(sh(f"readlink {link}").strip() == target, f"dev-shm link of the running {A} changed")
              check(machine.execute("grep -qx EXIT-1 /tmp/hs-shm1.log")[0] != 0, "shm instance 1 exited early")  # noqa: F821

          with subtest("per-app-dev-shm: removed after the last instance"):
              alice(f"echo done > {target}/vmtest-done")
              machine.wait_until_succeeds("grep -qx EXIT-1 /tmp/hs-shm1.log", timeout=60)  # noqa: F821
              # once instance 1 has exited, a launch 3 s after the per-app
              # lock file was made collects the directory
              machine.wait_until_succeeds(as_alice(f"{app('plain')} true && test ! -e {target} && test ! -L {link}"), timeout=60)  # noqa: F821

          with subtest("USB portal: devices in the VM"):
              # udev's usb_id has named them
              machine.log(sh("grep -H . /sys/bus/usb/devices/*/idVendor /sys/bus/usb/devices/*/idProduct || true"))  # noqa: F821
              machine.wait_until_succeeds("udevadm info --export-db | grep -qx 'E: ID_VENDOR_ID=0403'", timeout=60)
              sh("udevadm info --export-db | grep -qx 'E: ID_VENDOR_ID=0627'")
              v = alice(
                  f"{CFG['gdbus']} call --session --dest org.freedesktop.portal.Desktop "
                  "--object-path /org/freedesktop/portal/desktop "
                  "--method org.freedesktop.DBus.Properties.Get org.freedesktop.portal.Usb version"
              )
              machine.log(f"USB portal version: {v.strip()}")  # noqa: F821

          ENUM = (
              "gdbus call --session --dest org.freedesktop.portal.Desktop "
              "--object-path /org/freedesktop/portal/desktop "
              "--method org.freedesktop.portal.Usb.EnumerateDevices '@a{sv} {}'"
          )


          def enumerated(n: str) -> tuple[list[str], str]:
              out = inside_ok(n, ENUM)
              return sorted(re.findall(r"'ID_VENDOR_ID': <'([0-9a-fA-F]{4})'>", out)), out


          def usb_info(n: str) -> dict[str, str]:
              return parse_keyfile(inside_ok(n, "cat /.flatpak-info")).get("USB Devices", {})

          with subtest("USB portal: the lists decide what it enumerates"):
              got, out = enumerated("usbvnd")
              check(got == ["0403"], f"usbvnd: {got}\n{out}")
              check(klist(usb_info("usbvnd").get("enumerable-devices")) == ["vnd:0403"], f"usbvnd: {usb_info('usbvnd')}")
              got, out = enumerated("usbdev")
              check(got == ["0627"], f"usbdev: {got}\n{out}")
              got, out = enumerated("usbhide")
              check("0403" not in got and "0627" in got and "1d6b" in got, f"usbhide: {got}\n{out}")
              info = usb_info("usbhide")
              check(klist(info.get("enumerable-devices")) == ["all"] and klist(info.get("hidden-devices")) == ["vnd:0403"], f"usbhide: {info}")
              for n in ("plain", "devusb"):
                  got, out = enumerated(n)
                  check(got == [], f"{n}: the portal lists {got}\n{out}")
                  check(usb_info(n) == {}, f"{n}: [USB Devices] {usb_info(n)}")

          with subtest("--device=usb: raw access to /dev/bus/usb"):
              out = inside_ok("devusb", "ls -A /dev/bus/usb")
              check(out.split() != [], f"devusb: empty /dev/bus/usb: {out!r}")
              for n in ("plain", "usbvnd"):
                  out = inside_ok(n, "test -e /dev/bus/usb && echo PRESENT || echo ABSENT")
                  check(out.strip() == "ABSENT", f"{n}: /dev/bus/usb is there")

          USB_CONSENT = "${usbConsent}"
          USB_LOG = "${usbLog}"


          def acquire(n: str, devs: list[str], writable: bool = False) -> dict:
              """usbclient.py's report for AcquireDevices of devs from app n."""
              args = " ".join(["--writable"] * writable + [shlex.quote(d) for d in devs])
              out = inside_ok(n, f"vmtest-usbclient {args}")
              return json.loads(out.strip().splitlines()[-1])


          def consent_calls() -> list[dict]:
              status, out = machine.execute(f"cat {USB_LOG}")  # noqa: F821
              return [json.loads(line) for line in out.splitlines() if line.strip()] if status == 0 else []


          def no_fd(r: dict) -> bool:
              return not any(x.get("success") for x in r["results"])

          with subtest("USB portal: AcquireDevices refused at the consent step"):
              enum = acquire("usbvnd", [])["enumerated"]
              check([d["vendor"] for d in enum.values()] == ["0403"], f"usbvnd: {enum}")
              ((serial, serial_dev),) = enum.items()
              ((tablet, tablet_dev),) = acquire("usbdev", [])["enumerated"].items()
              check(tablet_dev["vendor"] == "0627", f"usbdev: {tablet_dev}")
              # the node is the user's to read, not to write (no seat ACL in the test session)
              node = serial_dev["device_file"]
              alice(f"test -r {node}")
              check(machine.execute(as_alice(f"test -w {node}"))[0] != 0, f"{node} is writable by alice")  # noqa: F821
              sh(f"echo deny > {USB_CONSENT}")
              r = acquire("usbvnd", [serial])
              check(r["acquire_error"] is None and r["handle"] is not None, f"usbvnd (refused): {r}")
              check(r["handle_expected"], f"usbvnd (refused): request path not derived from handle_token: {r}")
              check(r["response"] == 1, f"usbvnd (refused): response {r['response']}: {r}")
              check(r["finish_error"] is not None and no_fd(r), f"usbvnd (refused) got a device: {r}")
              calls = consent_calls()
              check(len(calls) == 1, f"consent asked {len(calls)} times: {calls}")
              c = calls[-1]
              check(c["app_id"] == ids["usbvnd"] and c["decision"] == "deny", f"consent call: {c}")
              check([(d["id"], d["vendor"]) for d in c["devices"]] == [(serial, "0403")], f"consent call: {c}")

          with subtest("USB portal: AcquireDevices approved hands over a read-only fd on the device"):
              sh(f"echo allow > {USB_CONSENT}")
              for n, dev, vendor, product in (("usbvnd", serial, "0403", "6001"), ("usbdev", tablet, "0627", "0001")):
                  r = acquire(n, [dev])
                  check(r["acquire_error"] is None and r["response"] == 0 and r["finish_error"] is None, f"{n} (approved): {r}")
                  check(r["handle_expected"], f"{n} (approved): request path not derived from handle_token: {r}")
                  check(len(r["results"]) == 1 and r["results"][0]["id"] == dev and r["results"][0]["success"], f"{n} (approved): {r}")
                  got = r["results"][0]
                  # 189: usb_device; the descriptor read from the fd names the device
                  check(got.get("fd_major") == 189 and got.get("fd_mode") == "r", f"{n}: fd {got}")
                  check((got.get("fd_vendor"), got.get("fd_product")) == (vendor, product), f"{n}: descriptor {got}")
                  c = consent_calls()[-1]
                  check(c["app_id"] == ids[n] and c["decision"] == "allow" and [d["id"] for d in c["devices"]] == [dev], f"consent call: {c}")
              # the approval is the app's own, in the permission store's usb table
              store = (
                  f"{CFG['gdbus']} call --session --dest org.freedesktop.impl.portal.PermissionStore "
                  "--object-path /org/freedesktop/impl/portal/PermissionStore "
                  "--method org.freedesktop.impl.portal.PermissionStore."
              )
              table = alice(f"{store}List usb")

              def stored(vendor: str, product: str) -> str:
                  keys = re.findall(rf"'(usb:{vendor}/{product}/[^']*)'", table)
                  check(len(keys) == 1, f"permission store usb table ({vendor}:{product}): {table}")
                  return alice(f"{store}Lookup usb {shlex.quote(keys[0])}")

              perms = stored("0403", "6001")
              check(f"'{ids['usbvnd']}': ['yes']" in perms, f"permission store (serial): {perms}")
              check(ids["usbdev"] not in perms, f"permission store (serial): {perms}")
              perms = stored("0627", "0001")
              check(f"'{ids['usbdev']}': ['yes']" in perms, f"permission store (tablet): {perms}")
              check(ids["usbvnd"] not in perms, f"permission store (tablet): {perms}")

          with subtest("USB portal: each app is asked and recorded under its own id"):
              # usbvnd2 has the same list as usbvnd but an app id of its own:
              # the consent step is asked for that id, and the store records
              # nothing for it when it is refused (xdg-desktop-portal writes
              # an entry only for a granted device)
              check(ids["usbvnd"] != ids["usbvnd2"], f"usbvnd and usbvnd2 share an app id: {ids}")
              sh(f"echo deny > {USB_CONSENT}")
              asked = len(consent_calls())
              r = acquire("usbvnd2", [serial])
              check(r["acquire_error"] is None and r["handle_expected"], f"usbvnd2: {r}")
              check(r["response"] == 1 and no_fd(r), f"usbvnd2 got usbvnd's device: {r}")
              calls = consent_calls()[asked:]
              check(len(calls) == 1, f"usbvnd2: consent asked {len(calls)} times: {calls}")
              check(calls[0]["app_id"] == ids["usbvnd2"] and calls[0]["decision"] == "deny", f"consent call: {calls[0]}")
              perms = stored("0403", "6001")
              check(f"'{ids['usbvnd']}': ['yes']" in perms, f"permission store (serial): {perms}")
              check(ids["usbvnd2"] not in perms, f"permission store (serial): {perms}")

          with subtest("USB portal: refused before the consent step"):
              asked = len(consent_calls())
              # writable access to a node the user cannot write
              r = acquire("usbvnd", [serial], writable=True)
              check(r["acquire_error"] is not None and "NotAllowed" in r["acquire_error"] and no_fd(r), f"usbvnd (writable): {r}")
              # devices outside the app's list, even with an approval of another app on record
              for n, dev in (("plain", serial), ("devusb", serial), ("usbhide", serial), ("usbdev", serial), ("usbvnd", tablet)):
                  r = acquire(n, [dev])
                  check(r["acquire_error"] is not None and "NotAllowed" in r["acquire_error"], f"{n} ({dev}): {r}")
                  check(r["handle"] is None and no_fd(r), f"{n} ({dev}) got a device: {r}")
              r = acquire("usbvnd", ["no-such-device"])
              check(r["acquire_error"] is not None and "InvalidArgument" in r["acquire_error"], f"usbvnd (unknown id): {r}")
              check(len(consent_calls()) == asked, f"consent asked for a refused call: {consent_calls()[asked:]}")
    '';
}
