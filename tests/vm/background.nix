# SPDX-License-Identifier: GPL-3.0-or-later
#
# vm-background: the `flatpak` shim (docs/architecture.md 6.15) with the
# portals that write `flatpak run` command lines. Default (no system
# Flatpak): the shim is on by default and the only `flatpak`.
# `withFlatpak = true` (vm-background-flatpak): services.flatpak.enable
# plus the opt-in flatpakShim.enable, the shim in front of the real one.
# A non-interactive portal backend (bgbackend.py) answers the Background
# and DynamicLauncher portals; the background permission is set in the
# permission store, so no dialog is ever asked for.
#
#   * wiring: `flatpak` resolves to the shim in the login shell, in the
#     systemd user manager's PATH (what systemd-xdg-autostart-generator
#     resolves Exec with) and in xdg-desktop-portal's PATH (DynamicLauncher
#     Launch); /etc/flatnix/apps.json indexes the system app for everyone
#     and the user's own app for that user only;
#   * Background: a sandboxed app calls RequestBackground with autostart;
#     the portal writes ~/.config/autostart/<appId>.desktop with
#     `Exec=flatpak run --command=<cmd> <appId> <args>`; the generator's
#     unit runs it through the shim and the app starts in its flatnix
#     sandbox (/.flatpak-info app id); the same Exec through the login
#     shell does too;
#   * background monitor: a running instance is listed by `flatpak ps` and
#     in org.freedesktop.background.Monitor's BackgroundApps (with its
#     SetStatus message); `flatpak kill <appId>` ends it; with the
#     background permission "no" the portal's monitor kills it;
#   * DynamicLauncher: PrepareInstall + Install write a launcher with a
#     `flatpak run` Exec; Launch (from the portal's PATH) and `gio launch`
#     (from the session's) start the app sandboxed;
#   * planted autostart entries (an unknown or path-like app id,
#     --command outside the closure or with `..`, a sandbox option) run
#     nothing on the host; one with a bare in-closure --command runs inside
#     the app's sandbox;
#   * real Flatpak (withFlatpak): every other call reaches it unchanged
#     (--version, remotes, list, an unknown app id gets its error); without
#     it they exit 127 and ps/kill are the shim's own.
{
  pkgs,
  flatnixModule,
  common,
  preconditionsOnly ? false,
  withFlatpak ? false,
  ...
}:

let
  inherit (pkgs) lib;
  py = pkgs.python3.withPackages (ps: [ ps.pygobject3 ]);
  typelibs = lib.concatStringsSep ":" [
    "${lib.getLib pkgs.glib}/lib/girepository-1.0"
    "${lib.getLib pkgs.gobject-introspection}/lib/girepository-1.0"
  ];
  pyBin = name: script: ''
    cat > ${name} <<EOF
    #!${pkgs.bash}/bin/bash
    export GI_TYPELIB_PATH=${typelibs}
    exec ${py}/bin/python3 -I ${script} "\$@"
    EOF
    chmod 0755 ${name}
  '';

  # The test app: its desktop entry starts it without arguments.
  mkBgApp =
    pname:
    pkgs.runCommand "${pname}-1" { } ''
      mkdir -p $out/bin $out/share/applications
      ${pyBin "$out/bin/${pname}" ./bgapp.py}
      cat > $out/share/applications/${pname}.desktop <<EOF
      [Desktop Entry]
      Type=Application
      Name=flatnix VM test (${pname})
      Exec=${pname}
      Terminal=false
      Categories=Utility;
      EOF
    '';
  bgApp = mkBgApp "flatnix-vmtest-bg";
  userApp = mkBgApp "flatnix-vmtest-bguser";

  backend =
    pkgs.runCommand "flatnix-vmtest-portal-backend"
      {
        passthru.flatnixSkip = true;
      }
      ''
        mkdir -p $out/libexec $out/share/xdg-desktop-portal/portals $out/share/dbus-1/services
        ${pyBin "$out/libexec/flatnix-vmtest-portal" ./bgbackend.py}
        cat > $out/share/xdg-desktop-portal/portals/flatnixtest.portal <<EOF
        [portal]
        DBusName=org.freedesktop.impl.portal.desktop.flatnixtest
        Interfaces=org.freedesktop.impl.portal.Background;org.freedesktop.impl.portal.DynamicLauncher;
        EOF
        cat > $out/share/dbus-1/services/org.freedesktop.impl.portal.desktop.flatnixtest.service <<EOF
        [D-BUS Service]
        Name=org.freedesktop.impl.portal.desktop.flatnixtest
        Exec=$out/libexec/flatnix-vmtest-portal
        EOF
      '';
in
{
  name = if withFlatpak then "flatnix-background-flatpak" else "flatnix-background";

  nodes.machine =
    { ... }:
    {
      imports = [
        flatnixModule
        common.sessionModule
      ];
      services.flatpak.enable = withFlatpak;
      security.flatnix = {
        enable = true;
        apps.flatnix-vmtest-bg.appId = "org.flatnix.VmBackground";
        apps.flatnix-vmtest-bguser.appId = "org.flatnix.VmBackgroundUser";
      }
      // lib.optionalAttrs withFlatpak {
        flatpakShim.enable = true;
        # Spawn would give way to the system Flatpak with a warning
        spawn.enable = false;
      };
      environment.systemPackages = [
        bgApp
        pkgs.glib.bin # gio launch
      ];
      users.users.${common.user}.packages = [ userApp ];
      xdg.portal = {
        extraPortals = [ backend ];
        config.common = {
          "org.freedesktop.impl.portal.Background" = [ "flatnixtest" ];
          "org.freedesktop.impl.portal.DynamicLauncher" = [ "flatnixtest" ];
        };
      };
    };

  testScript =
    { nodes, ... }:
    common.prelude (
      {
        inherit preconditionsOnly withFlatpak;
        realFlatpak = "${nodes.machine.services.flatpak.package}/bin/flatpak";
      }
      // common.nodeCfg nodes
    )
    + ''
      import shlex as _shlex

      APP = "org.flatnix.VmBackground"
      UAPP = "org.flatnix.VmBackgroundUser"
      DATA = f"{HOME}/.var/app/{APP}/data"
      BG = "flatnix-vmtest-bg"
      GDBUS = CFG["gdbus"]
      PS = "flatpak ps --columns=instance,application"


      def marker_path(tag: str, app: str = APP) -> str:
          return f"{HOME}/.var/app/{app}/data/bg-marker-{tag}.json"


      def clear_marker(tag: str, app: str = APP) -> None:
          sh(f"rm -f {marker_path(tag, app)}")


      def wait_marker(tag: str, app: str = APP, timeout: int = 60) -> dict:
          """The app ran in its flatnix sandbox: the marker is in its
          per-app data directory and carries its /.flatpak-info."""
          p = marker_path(tag, app)
          try:
              machine.wait_until_succeeds(f"test -s {p}", timeout=timeout)
          except Exception as e:
              log = machine.execute(f"journalctl _UID={UID} --no-pager -o cat | tail -n 60")[1]
              raise AssertionError(f"no marker {tag} of {app}: {e}\n{log}") from e
          m = read_json(p)
          info = m["flatpak_info"]
          check(isinstance(info, str), f"{tag}: not sandboxed (no /.flatpak-info): {m}")
          kf = parse_keyfile(info)
          check(kf["Application"]["name"] == app, f"{tag}: sandbox of {kf['Application']['name']}")
          check("flatnix-version" in kf["Instance"], f"{tag}: not a flatnix instance: {kf['Instance']}")
          check(m["xdg_data_home"] == f"{HOME}/.var/app/{app}/data", f"{tag}: XDG_DATA_HOME {m}")
          return m


      def set_bg_permission(value: str) -> None:
          alice(
              f"{GDBUS} call --session --dest org.freedesktop.impl.portal.PermissionStore "
              "--object-path /org/freedesktop/impl/portal/PermissionStore "
              "--method org.freedesktop.impl.portal.PermissionStore.SetPermission "
              f"background true background {APP} \"['{value}']\""
          )


      def autostart_units() -> list[str]:
          out = alice("systemctl --user list-unit-files --no-legend 'app-*@autostart.service' || true")
          return [ln.split()[0] for ln in out.splitlines() if ln.strip()]


      def instances() -> str:
          return alice(f"{PS} 2>&1 || true")


      def ps_has(app: str) -> bool:
          return any(app in ln.split() for ln in instances().splitlines())


      def hold(tag: str) -> None:
          sh(f"rm -f {DATA}/release-{tag}")
          sh(f"{as_alice(f'flatpak run {APP} hold {tag}')} >/tmp/hold-{tag}.out 2>/tmp/hold-{tag}.err &")
          wait_marker(tag)


      def is_shim(path: str) -> bool:
          real = sh(f"readlink -f {path}").strip()
          bindir = real.rsplit("/", 1)[0]
          return sh(f"test -e {bindir}/../share/flatnix-shim/config.json && echo y || echo n").strip() == "y"


      with subtest("session preconditions (sway, portal, host services)"):
          start_session()

      if not CFG["preconditionsOnly"]:
          with subtest("wiring: flatpak is the shim for the session, the user manager and the portal"):
              login = alice("command -v flatpak").strip()
              check(is_shim(login), f"login shell flatpak {login} is not the shim")
              mgr_path = alice("systemctl --user show-environment | sed -n 's/^PATH=//p'").strip()
              mgr = alice(f"env -i PATH={_shlex.quote(mgr_path)} sh -c 'command -v flatpak'").strip()
              check(is_shim(mgr), f"user manager PATH ({mgr_path}) finds {mgr}, not the shim")
              # the portal is up (start_session activated it)
              pid = alice("systemctl --user show -P MainPID xdg-desktop-portal.service").strip()
              ppath = sh(f"tr '\\0' '\\n' < /proc/{pid}/environ | sed -n 's/^PATH=//p'").strip()
              pflatpak = alice(f"env -i PATH={_shlex.quote(ppath)} sh -c 'command -v flatpak'").strip()
              check(is_shim(pflatpak), f"xdg-desktop-portal PATH ({ppath}) finds {pflatpak}")
              idx = read_json("/etc/flatnix/apps.json")
              machine.log(f"app index: {idx}")
              check(APP in idx["apps"] and idx["apps"][APP].startswith("/nix/store/"), f"index: {idx}")
              check(UAPP in idx["users"].get(CFG["user"], {}) and UAPP not in idx["apps"], f"index: {idx}")
              check(sh("readlink -f /etc/flatnix/apps.json").startswith("/nix/store/"), "index not in the store")

          with subtest("the real flatpak gets everything else"):
              if CFG["withFlatpak"]:
                  ver = alice("flatpak --version").strip()
                  check(ver.startswith("Flatpak "), f"flatpak --version: {ver}")
                  alice("flatpak remotes >/dev/null && flatpak list >/dev/null")
                  st, out = machine.execute(as_alice("flatpak run org.example.NotInstalled 2>&1"))
                  check(st != 0 and "flatnix" not in out and "not installed" in out,
                        f"unknown app id did not reach the real flatpak ({st}): {out}")
              else:
                  for cmd in ("--version", "remotes", "run org.example.NotInstalled"):
                      st, out = machine.execute(as_alice(f"flatpak {cmd} 2>&1"))
                      check(st == 127 and "no real flatpak" in out, f"flatpak {cmd} ({st}): {out}")

          with subtest("the per-user app runs for its user only"):
              alice(f"flatpak run {UAPP} marker useridx")
              wait_marker("useridx", UAPP)
              # root (another user) is not given alice's app
              st, out = machine.execute(f"/run/current-system/sw/bin/flatpak run {UAPP} marker root 2>&1")
              check(st != 0, f"root ran alice's app through the shim: {out}")

          with subtest("Background: RequestBackground with autostart writes a flatpak run entry"):
              set_bg_permission("yes")
              out = alice_run(f"{BG} request {BG} marker autostart", "/tmp/bg-request.err")
              res = json.loads(out.strip().splitlines()[-1])
              check(res["response"] == 0 and res["results"].get("background") is True
                    and res["results"].get("autostart") is True, f"RequestBackground: {res}")
              entry = parse_keyfile(sh(f"cat {HOME}/.config/autostart/{APP}.desktop"))["Desktop Entry"]
              EXEC = f"flatpak run --command={BG} {APP} marker autostart"
              check(entry["Exec"] == EXEC, f"autostart Exec: {entry}")
              check(entry.get("X-Flatpak") == APP and entry.get("X-XDP-Autostart") == APP, f"{entry}")

          with subtest("login autostart: systemd-xdg-autostart-generator runs it through the shim"):
              clear_marker("autostart")
              alice("systemctl --user daemon-reload")
              unit = f"app-{APP}@autostart.service"
              check(unit in autostart_units(), f"no {unit}: {autostart_units()}")
              cat = alice(f"systemctl --user cat {unit}")
              m = re.search(r"^ExecStart=:?(\S+) (.*)$", cat, re.M)
              check(m is not None, f"{unit} has no ExecStart:\n{cat}")
              assert m is not None
              check(is_shim(m.group(1)), f"{unit} ExecStart:\n{cat}")
              check(m.group(2) == EXEC.split(" ", 1)[1], f"{unit} arguments: {m.group(2)}")
              alice(f"systemctl --user start {unit}")
              mk = wait_marker("autostart")
              check(mk["argv"] == ["marker", "autostart"], f"autostart argv {mk['argv']}")
              # the same line through the session's PATH
              clear_marker("autostart")
              alice(EXEC)
              wait_marker("autostart")

          with subtest("background monitor, ps and kill"):
              hold("bg1")
              machine.wait_until_succeeds("test -s /tmp/hold-bg1.out", timeout=60)
              check(json.loads(sh("cat /tmp/hold-bg1.out").splitlines()[0])["set_status"] == "ok",
                    "SetStatus failed: " + sh("cat /tmp/hold-bg1.out /tmp/hold-bg1.err"))
              check(ps_has(APP), f"flatpak ps does not list {APP}:\n{instances()}")
              mon = (f"{GDBUS} call --session --dest org.freedesktop.background.Monitor "
                     "--object-path /org/freedesktop/background/monitor --method "
                     "org.freedesktop.DBus.Properties.Get org.freedesktop.background.Monitor BackgroundApps")
              machine.wait_until_succeeds(as_alice(f"{mon} | grep -F {APP} | grep -F 'flatnix bg1'"), timeout=60)
              alice(f"flatpak kill {APP}")
              machine.wait_until_fails(as_alice(f"{PS} | grep -F {APP}"), timeout=30)
              # the portal kills a background app without the permission
              set_bg_permission("no")
              hold("bg2")
              machine.wait_until_fails(as_alice(f"{PS} | grep -F {APP}"), timeout=90)
              set_bg_permission("yes")
              sh(f"touch {DATA}/release-bg1 {DATA}/release-bg2")

          with subtest("DynamicLauncher: an installed launcher starts the app sandboxed"):
              clear_marker("dl")
              out = alice_run(f"{BG} dl-install launcher1 '{BG} marker dl'", "/tmp/bg-dl.err")
              res = json.loads(out.strip().splitlines()[-1])
              machine.log(f"dynamic launcher: {res}")
              check(res["prepare"]["response"] == 0 and res.get("Install") == "ok"
                    and res.get("Launch") == "ok", f"DynamicLauncher: {res}")
              did = f"{APP}.launcher1.desktop"
              path = f"{HOME}/.local/share/xdg-desktop-portal/applications/{did}"
              entry = parse_keyfile(sh(f"cat {path}"))["Desktop Entry"]
              check(entry["Exec"] == f"flatpak run --command={BG} '{APP}' marker dl", f"launcher: {entry}")
              check(entry.get("X-Flatpak") == APP, f"launcher: {entry}")
              sh(f"test -L {HOME}/.local/share/applications/{did}")
              wait_marker("dl")  # started by the portal's Launch
              clear_marker("dl")
              alice(f"gio launch {HOME}/.local/share/applications/{did}")
              wait_marker("dl")

          with subtest("planted autostart entries run nothing on the host"):
              planted = {
                  "planted_unknown": "flatpak run --command=touch org.flatnix.DoesNotExist /tmp/vmtest-planted-unknown",
                  "planted_path": "flatpak run ../../../run/current-system/sw/bin/touch /tmp/vmtest-planted-path",
                  "planted_outside": f"flatpak run --command=/run/current-system/sw/bin/touch {APP} /tmp/vmtest-planted-outside",
                  "planted_dotdot": f"flatpak run --command=/nix/store/../run/current-system/sw/bin/touch {APP} /tmp/vmtest-planted-dotdot",
                  "planted_option": f"flatpak run --filesystem=host --command=touch {APP} /tmp/vmtest-planted-option",
                  "planted_sandbox": f"flatpak run --command=touch {APP} /tmp/vmtest-planted-sandbox",
              }
              for name, ex in planted.items():
                  alice(f"printf '[Desktop Entry]\\nType=Application\\nName={name}\\nExec={ex}\\n' "
                        f"> {HOME}/.config/autostart/{name}.desktop")
              alice("systemctl --user daemon-reload")
              units = autostart_units()
              for name, ex in planted.items():
                  unit = f"app-{name}@autostart.service"
                  check(unit in units, f"no {unit}: {units}")
                  ust, _ = machine.execute(as_alice(f"systemctl --user start {unit}"))
                  st, out = machine.execute(as_alice(f"{ex} 2>&1"))
                  machine.log(f"{name}: unit {ust}, shell {st}: {out.strip()}")
                  if name == "planted_sandbox":
                      check(st == 0, f"{name}: the in-closure command did not run in the sandbox: {out}")
                  else:
                      check(st != 0, f"{name} exited {st}: {out}")
              sh("sleep 2")
              left = sh("ls /tmp | grep vmtest-planted || true").split()
              check(left == [], f"planted entries ran on the host: {left}")
              for name in planted:
                  alice(f"rm -f {HOME}/.config/autostart/{name}.desktop")
              alice("systemctl --user daemon-reload")

          with subtest("removing the autostart entry"):
              alice(f"rm -f {HOME}/.config/autostart/{APP}.desktop")
              alice("systemctl --user daemon-reload")
              check(f"app-{APP}@autostart.service" not in autostart_units(), "autostart unit left")
    '';
}
