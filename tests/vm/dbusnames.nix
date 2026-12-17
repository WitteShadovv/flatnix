# SPDX-License-Identifier: GPL-3.0-or-later
#
# vm-dbus-names: session-bus names an app asks for from inside its sandbox,
# as Flatpak answers them (tests/proxy_parity.py checks the same rules for
# every Flathub app without a VM).
#   * a tray item name outside the app's Flathub grants: com.protonvpn.www
#     (sessionBus: org.kde.StatusNotifierWatcher talk, proton.vpn.app.gtk
#     own) asks for org.kde.StatusNotifierItem-proton.vpn.app.gtk-<pid>
#     with dbus-python while a watcher runs on the host. The proxy hides the
#     name: ServiceUnknown, as under Flatpak, where the unpatched app dies of
#     it. Names under the app ID and its own grant work. The app is PID 2 in
#     its sandbox, as under Flatpak.
#   * FLATNIX_LOG_DBUS=session names the refused request in the proxy's log
#     (docs/troubleshooting.md).
#   * the grants docs/troubleshooting.md recommends, through
#     apps.<name>.permissions: --own-name=<item name's parent>.* and KDE's
#     org.kde.StatusNotifierItem-2-1 work; nothing else under org.kde does.
{
  flatnixModule,
  common,
  pkgs,
  preconditionsOnly ? false,
  ...
}:

let
  py = pkgs.python3.withPackages (ps: [ ps.dbus-python ]);
  mkTrayApp =
    pname:
    pkgs.runCommand "${pname}-1" { } ''
      mkdir -p $out/bin $out/share/applications
      printf '#!${pkgs.runtimeShell}\nexec ${py}/bin/python3 -I ${./trayclient.py} "$@"\n' \
        > $out/bin/${pname}
      chmod +x $out/bin/${pname}
      printf '[Desktop Entry]\nType=Application\nName=${pname}\nExec=${pname}\n' \
        > $out/share/applications/${pname}.desktop
    '';
  # the Flathub entry's permissions, unchanged
  trayApp = mkTrayApp "flatnix-vmtest-tray";
  # strict, plus the grants an owner adds for a tray item
  grantApp = mkTrayApp "flatnix-vmtest-traygrant";
in
{
  name = "flatnix-dbus-names";

  nodes.machine =
    { ... }:
    {
      imports = [
        flatnixModule
        common.sessionModule
      ];
      security.flatnix = {
        enable = true;
        apps.flatnix-vmtest-tray.appId = "com.protonvpn.www";
        apps.flatnix-vmtest-traygrant.permissions = [
          "--talk-name=org.kde.StatusNotifierWatcher"
          "--own-name=org.kde.StatusNotifierItem-proton.vpn.app.*"
          "--own-name=org.kde.StatusNotifierItem-2-1"
        ];
      };
      users.users.${common.user}.packages = [
        trayApp
        grantApp
      ];
      # the host's tray (a StatusNotifierWatcher), and a host service under
      # org.kde that no grant here covers
      systemd.user.services = {
        vmtest-sni-watcher = {
          description = "org.kde.StatusNotifierWatcher (flatnix VM tests)";
          serviceConfig = {
            Type = "dbus";
            BusName = "org.kde.StatusNotifierWatcher";
            ExecStart = "${common.matchedApp}/bin/flatnix-vmtest-app-service org.kde.StatusNotifierWatcher --forever";
          };
        };
        vmtest-kwin = {
          description = "org.kde.KWin stand-in (flatnix VM tests)";
          serviceConfig = {
            Type = "dbus";
            BusName = "org.kde.KWin";
            ExecStart = "${common.matchedApp}/bin/flatnix-vmtest-app-service org.kde.KWin --forever";
          };
        };
      };
    };

  testScript =
    { nodes, ... }:
    common.prelude (
      {
        inherit preconditionsOnly;
      }
      // common.nodeCfg nodes
    )
    + ''
      SNI = "org.kde.StatusNotifierItem-proton.vpn.app.gtk-{pid}"
      UNKNOWN = "org.freedesktop.DBus.Error.ServiceUnknown"
      DENIED = "org.freedesktop.DBus.Error.AccessDenied"
      with subtest("session preconditions"):
          start_session()
          alice("systemctl --user start vmtest-sni-watcher.service vmtest-kwin.service")

      if not CFG["preconditionsOnly"]:
          with subtest("a tray item name outside the Flathub grants is refused, as in Flatpak"):
              _, prof_path, _ = wrapper_script(f"/etc/profiles/per-user/{CFG['user']}/bin/flatnix-vmtest-tray")
              prof = read_json(prof_path)
              check(prof["appId"] == "com.protonvpn.www", f"app ID {prof['appId']}")
              check(
                  prof["permissions"]["sessionBus"]
                  == {
                      "org.freedesktop.secrets": "talk",
                      "org.kde.StatusNotifierWatcher": "talk",
                      "proton.vpn.app.gtk": "own",
                  },
                  f"session bus {prof['permissions']['sessionBus']}",
              )
              names = [
                  SNI,
                  "org.kde.StatusNotifierItem-com.protonvpn.www-{pid}",
                  "com.protonvpn.www.StatusNotifierItem-{pid}",
                  "org.mpris.MediaPlayer2.com.protonvpn.www.x",
                  "proton.vpn.app.gtk",
                  "org.kde.StatusNotifierWatcher",
                  "org.kde.KWin",
              ]
              res = json.loads(alice_run(
                  "flatnix-vmtest-tray " + " ".join(shlex.quote(n) for n in names), "/tmp/tray.err"
              ))
              machine.log(f"tray: {res}")
              # Flatpak runs the app as PID 2 (bwrap's init is PID 1)
              check(res["pid"] == 2, f"PID in the sandbox: {res['pid']}")
              check(res["watcher"], "the host's StatusNotifierWatcher is not visible")
              want = {
                  "org.kde.StatusNotifierItem-proton.vpn.app.gtk-2": UNKNOWN,
                  "org.kde.StatusNotifierItem-com.protonvpn.www-2": UNKNOWN,
                  "com.protonvpn.www.StatusNotifierItem-2": "granted",
                  "org.mpris.MediaPlayer2.com.protonvpn.www.x": "granted",
                  "proton.vpn.app.gtk": "granted",
                  "org.kde.StatusNotifierWatcher": DENIED,
                  "org.kde.KWin": UNKNOWN,
              }
              check(res["names"] == want, f"replies {res['names']}, want {want}")

          with subtest("FLATNIX_LOG_DBUS names the refused RequestName"):
              alice_run(
                  f"FLATNIX_LOG_DBUS=session flatnix-vmtest-tray {shlex.quote(SNI)} > /tmp/tray.log",
                  "/tmp/tray-log.err",
              )
              # the proxy writes its log until it exits, after the app
              refused = "Filtering message due to arg0 org.kde.StatusNotifierItem-proton.vpn.app.gtk-2"
              wait = f"until grep -qF {shlex.quote(refused)} /tmp/tray.log /tmp/tray-log.err; do sleep 1; done"
              status, _ = machine.execute(f"timeout 30 sh -c {shlex.quote(wait)}")
              proxy_log = sh("cat /tmp/tray.log /tmp/tray-log.err")
              check(status == 0, f"no refused RequestName in the proxy log:\n{proxy_log[-3000:]}")

          with subtest("the recommended --own-name grants work and open nothing else"):
              names = [
                  SNI,
                  "org.kde.StatusNotifierItem-{pid}-1",
                  "org.kde.StatusNotifierItem-{pid}-2",
                  "org.kde.StatusNotifierItem-other-{pid}",
                  "org.kde.KWin",
              ]
              res = json.loads(alice_run(
                  "flatnix-vmtest-traygrant " + " ".join(shlex.quote(n) for n in names),
                  "/tmp/traygrant.err",
              ))
              machine.log(f"traygrant: {res}")
              check(res["pid"] == 2, f"PID in the sandbox: {res['pid']}")
              check(res["watcher"], "the host's StatusNotifierWatcher is not visible")
              want = {
                  "org.kde.StatusNotifierItem-proton.vpn.app.gtk-2": "granted",
                  "org.kde.StatusNotifierItem-2-1": "granted",
                  "org.kde.StatusNotifierItem-2-2": UNKNOWN,
                  "org.kde.StatusNotifierItem-other-2": UNKNOWN,
                  "org.kde.KWin": UNKNOWN,
              }
              check(res["names"] == want, f"replies {res['names']}, want {want}")
    '';
}
