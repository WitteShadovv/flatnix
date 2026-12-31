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
#   * notifyBlocked (docs/configuration.md, "Notifications for refused
#     D-Bus names"), with a notification daemon stub (notifyd.py) on the
#     host: the app with the option gets one notification for a refused
#     name, with the --own-name line, rate-limited within a launch; a
#     host-escape name (org.kde.KWin) gets one without a line; a call to a
#     name the app cannot see gets one with the --talk-name line; with
#     FLATNIX_LOG_DBUS set, a refusal gets none; the app without the option
#     gets none.
#   * a user directory that an app may write to and does not get
#     (docs/troubleshooting.md, "Saved files are gone"): said on stderr, in
#     one notification and by flatnix doctor until xdg-user-dirs-update ran.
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
  # the host's notification daemon: records every Notify call
  notifyd = pkgs.writeShellScript "flatnix-vmtest-notifyd" ''
    export GI_TYPELIB_PATH=${
      lib.concatStringsSep ":" [
        "${lib.getLib pkgs.glib}/lib/girepository-1.0"
        "${lib.getLib pkgs.gobject-introspection}/lib/girepository-1.0"
      ]
    }
    exec ${pkgs.python3.withPackages (ps: [ ps.pygobject3 ])}/bin/python3 -I ${./notifyd.py} "$@"
  '';
  inherit (pkgs) lib;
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
        apps.flatnix-vmtest-traygrant = {
          permissions = [
            "--talk-name=org.kde.StatusNotifierWatcher"
            "--own-name=org.kde.StatusNotifierItem-proton.vpn.app.*"
            "--own-name=org.kde.StatusNotifierItem-2-1"
            "--filesystem=xdg-download"
          ];
          notifyBlocked = true;
        };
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
        vmtest-notifyd = {
          description = "org.freedesktop.Notifications stub (flatnix VM tests)";
          serviceConfig = {
            Type = "dbus";
            BusName = "org.freedesktop.Notifications";
            ExecStart = "${notifyd} /tmp/vmtest-notifications.jsonl";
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
          alice(
              "systemctl --user start vmtest-sni-watcher.service vmtest-kwin.service"
              " vmtest-notifyd.service"
          )
          NOTES = "/tmp/vmtest-notifications.jsonl"

          def all_notifications():
              out = sh(f"cat {NOTES} 2>/dev/null || true")
              return [json.loads(x) for x in out.splitlines() if x.strip()]

          FIRST_START = " starts with empty settings"
          LOST_FILES = " loses the files that it saves"

          def notifications():
              # notifyBlocked's; the launcher's notices (run/notice.rs) are
              # checked on their own
              return [n for n in all_notifications() if not n["summary"].endswith((FIRST_START, LOST_FILES))]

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
              # notifyBlocked is off by default: refused names, no notification
              check("notifyBlocked" not in prof["options"], f"options {prof['options']}")
              check(notifications() == [], f"notifications without notifyBlocked: {notifications()}")
              # the first start created ~/.var/app/<id>: one notice naming flatnix-migrate
              first = wait_for(
                  lambda: [n for n in all_notifications() if n["summary"].endswith(FIRST_START)] or None,
                  timeout=15,
              ) or []
              check(
                  len(first) == 1
                  and first[0]["summary"] == "com.protonvpn.www" + FIRST_START
                  and "flatnix-migrate com.protonvpn.www" in first[0]["body"],
                  f"first-start notices: {first}",
              )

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

          with subtest("notifyBlocked: one notification with the Nix line, rate-limited"):
              _, gprof_path, _ = wrapper_script(f"/etc/profiles/per-user/{CFG['user']}/bin/flatnix-vmtest-traygrant")
              gprof = read_json(gprof_path)
              app_id = gprof["appId"]
              check(gprof["options"].get("notifyBlocked") is True, f"options {gprof['options']}")
              # the launch above was refused three names within moments:
              # the first gets the notification, the others fall under the
              # five-second spacing
              notes = wait_for(lambda: notifications() or None, timeout=30)
              machine.log(f"notifications: {notes}")
              check(len(notes) == 1, f"want one notification, got {notes}")
              n = notes[0]
              check(n["app"] == "flatnix" and n["actions"] == [], f"notification {n}")
              check(n["summary"] == f"{app_id}: D-Bus access refused", f"summary {n['summary']!r}")
              line = (
                  f'security.flatnix.apps."{app_id}".permissions ='
                  ' [ "--own-name=org.kde.StatusNotifierItem-2-2" ];'
              )
              check(line in n["body"], f"no Nix line in {n['body']!r}")

          with subtest("notifyBlocked: a host-escape name gets no line"):
              res = json.loads(alice_run("flatnix-vmtest-traygrant org.kde.KWin", "/tmp/traygrant2.err"))
              check(res["names"] == {"org.kde.KWin": UNKNOWN}, f"replies {res['names']}")
              notes = wait_for(lambda: notifications()[1:] or None, timeout=30)
              machine.log(f"notifications: {notes}")
              check(len(notes) == 1, f"want one more notification, got {notes}")
              body = notes[0]["body"]
              check("org.kde.KWin" in body, f"body {body!r}")
              check("permissions =" not in body and "--own-name" not in body, f"a line in {body!r}")
              check("4.3" in body, f"no link to the trade-off in {body!r}")

          with subtest("notifyBlocked: a call to a name the app cannot see gets the --talk-name line"):
              hidden = "org.flatnix.vmtest.Hidden"
              res = json.loads(alice_run(f"flatnix-vmtest-traygrant call:{hidden}", "/tmp/traygrant3.err"))
              check(res["names"].get(f"call:{hidden}") != "granted", f"replies {res['names']}")
              notes = wait_for(lambda: notifications()[2:] or None, timeout=30)
              machine.log(f"notifications: {notes}")
              check(len(notes) == 1, f"want one more notification, got {notes}")
              line = f'security.flatnix.apps."{app_id}".permissions = [ "--talk-name={hidden}" ];'
              check(line in notes[0]["body"], f"no Nix line in {notes[0]['body']!r}")

          with subtest("notifyBlocked: nothing is sent while FLATNIX_LOG_DBUS is set"):
              alice_run(
                  "FLATNIX_LOG_DBUS=session flatnix-vmtest-traygrant"
                  " 'org.kde.StatusNotifierItem-other-{pid}' > /tmp/traygrant4.log",
                  "/tmp/traygrant4.err",
              )
              refused = "Filtering message due to arg0 org.kde.StatusNotifierItem-other-2"
              wait = f"until grep -qF {shlex.quote(refused)} /tmp/traygrant4.log /tmp/traygrant4.err; do sleep 1; done"
              status, _ = machine.execute(f"timeout 30 sh -c {shlex.quote(wait)}")
              check(status == 0, "no refused RequestName in the proxy log")
              # the launcher would have sent it by now; give it a few seconds
              machine.sleep(5)  # sleep-ok: an absence check, nothing to wait on
              check(len(notifications()) == 3, f"notifications with FLATNIX_LOG_DBUS: {notifications()[3:]}")

          with subtest("a user directory that the app does not get is named until it is there"):
              WARNING = "What the app saves in xdg-download is lost when it closes"
              for f in ("traygrant", "traygrant2", "traygrant3"):
                  err = sh(f"cat /tmp/{f}.err")
                  check(err.count(WARNING) == 1, f"{f}: {err[-3000:]}")
              lost = [n for n in all_notifications() if n["summary"].endswith(LOST_FILES)]
              check(
                  len(lost) == 1 and lost[0]["summary"] == app_id + LOST_FILES and WARNING in lost[0]["body"],
                  f"lost-files notices: {lost}",
              )
              # another app may have written the file with the paths
              check(f"flatnix info {app_id}" in lost[0]["body"] and "/" not in lost[0]["body"], f"{lost}")
              out = machine.execute(as_alice("flatnix doctor"))[1]
              check(f"files saved in xdg-download are lost when the app closes ({app_id})" in out, out)
              # what the message says to do
              alice("${pkgs.xdg-user-dirs}/bin/xdg-user-dirs-update")
              alice_run("flatnix-vmtest-traygrant org.kde.KWin", "/tmp/traygrant5.err")
              err = sh("cat /tmp/traygrant5.err")
              check("is lost" not in err, f"with user-dirs.dirs: {err[-3000:]}")
              out = alice(f"flatnix info {app_id} --file-access ~/Downloads 2>&1")
              check(out.strip() == "read-write", f"~/Downloads: {out}")
              out = machine.execute(as_alice("flatnix doctor"))[1]
              check("PASS  user directories: " in out, out)
    '';
}
